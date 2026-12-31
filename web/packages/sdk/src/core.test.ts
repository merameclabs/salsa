// @salsa/sdk: the agent file, DPoP, tokens, errors, REST and MCP, against a stand-in server
// (fake-salsa.ts), as sdk/python/tests/test_core.py and test_desktop.py's first test.

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync, chmodSync } from 'node:fs';
import path from 'node:path';
import { after, beforeEach, test } from 'node:test';
import { inspect } from 'node:util';

import { CLIENT_NAME, PROTOCOL_VERSION, Salsa, SalsaError, VERSION, loadAgentFile, locate, parseServer } from './index.ts';
import { FakeSalsa, HANDLE, SERVER_URL, ToolError, picture, scratch, writeAgent, writeKey } from './fake-salsa.ts';
import { Transport } from './transport.ts';

const ENV = ['SALSA_AGENT_FILE', 'SALSA_STATE_DIR', 'XDG_STATE_HOME', 'HOME'] as const;
const saved = Object.fromEntries(ENV.map((name) => [name, process.env[name]]));
beforeEach(() => {
  for (const name of ENV) {
    if (saved[name] === undefined) delete process.env[name];
    else process.env[name] = saved[name];
  }
  delete process.env.SALSA_AGENT_FILE;
  delete process.env.SALSA_STATE_DIR;
  delete process.env.XDG_STATE_HOME;
});
after(() => {
  for (const name of ENV) {
    if (saved[name] === undefined) delete process.env[name];
    else process.env[name] = saved[name];
  }
});

async function rejection<E extends Error>(promise: Promise<unknown>, kind: new (...args: never[]) => E): Promise<E> {
  try {
    await promise;
  } catch (e) {
    assert.ok(e instanceof kind, `${String(e)} is a ${kind.name}`);
    return e;
  }
  assert.fail('it resolved');
}

function jwt(token: string): { header: Record<string, unknown>; claims: Record<string, unknown>; input: string; signature: Buffer } {
  const [h, c, s] = token.split('.');
  return {
    header: JSON.parse(Buffer.from(h!, 'base64url').toString()) as Record<string, unknown>,
    claims: JSON.parse(Buffer.from(c!, 'base64url').toString()) as Record<string, unknown>,
    input: `${h}.${c}`,
    signature: Buffer.from(s!, 'base64url'),
  };
}

async function verifies(token: string, jwk: JsonWebKey): Promise<boolean> {
  const { input, signature } = jwt(token);
  const key = await crypto.subtle.importKey('jwk', jwk, { name: 'ECDSA', namedCurve: 'P-256' }, false, ['verify']);
  return await crypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, key, new Uint8Array(signature), new TextEncoder().encode(input));
}

test('the agent file is found as salsa exec finds it', async () => {
  const tmp = scratch();
  const places = {
    arg: writeAgent(path.join(tmp, 'arg')),
    env: writeAgent(path.join(tmp, 'env')),
    stateDir: writeAgent(path.join(tmp, 'state'), {}, 'dev-agent.json'),
    stateEnv: writeAgent(path.join(tmp, 'state-env'), {}, 'dev-agent.json'),
    xdg: writeAgent(path.join(tmp, 'xdg', 'salsa'), {}, 'dev-agent.json'),
    home: writeAgent(path.join(tmp, 'home', '.local', 'state', 'salsa'), {}, 'dev-agent.json'),
  };
  process.env.HOME = path.join(tmp, 'home');
  // From the last of the six places to the first, each one found once it exists.
  assert.equal(locate().path, places.home);
  process.env.XDG_STATE_HOME = path.join(tmp, 'xdg');
  assert.equal(locate().path, places.xdg);
  process.env.SALSA_STATE_DIR = path.join(tmp, 'state-env');
  assert.equal(locate().path, places.stateEnv);
  assert.deepEqual(locate(undefined, path.join(tmp, 'state')), { path: places.stateDir, dev: true });
  process.env.SALSA_AGENT_FILE = places.env;
  assert.deepEqual(locate(undefined, path.join(tmp, 'state')), { path: places.env, dev: false });
  assert.equal(locate(places.arg, path.join(tmp, 'state')).path, places.arg);
  // Empty variables count as unset, as salsa exec takes them.
  process.env.SALSA_AGENT_FILE = '';
  process.env.SALSA_STATE_DIR = '';
  assert.equal(locate().path, places.xdg);
  // connect() reads the one it finds; its URL comes from it, or from `url`.
  assert.equal((await Salsa.connect()).url, SERVER_URL);
  assert.equal((await Salsa.connect({ url: 'https://example.test:9443/salsa/' })).url, 'https://example.test:9443/salsa');

  // Exact keys; relative paths are the file's directory's.
  const bad = path.join(tmp, 'bad');
  for (const [extra, want] of [
    [{ extra: 1 }, 'unknown field "extra"'],
    [{ url: 'http://x:1' }, 'must be https://HOST[:PORT]'],
    [{ url: 'http://127.0.0.1.example.com' }, 'http:// only for this machine'],
    [{ url: 'ftp://localhost' }, 'must be https://HOST[:PORT]'],
    [{ url: 'https://u@x:1' }, 'must be https://HOST[:PORT]'],
    [{ principal: 7 }, "principal isn't a string"],
    [{ ca_file: 'nope.pem' }, 'no such file'],
  ] as const) {
    const file = writeAgent(bad, extra);
    const e = await rejection(Salsa.connect({ agentFile: file }), SalsaError);
    assert.equal(e.code, 'agent_file');
    assert.ok(e.detail.includes(want), e.detail);
    assert.ok(e.detail.includes(extra === undefined || !('ca_file' in extra) ? file : path.join(bad, 'nope.pem')), e.detail);
  }
  // The app's agent file has the page's origin: no port on 443, and plain HTTP on a quick start's
  // localhost.
  for (const [url, port] of [
    ['https://salsa.example.com', 443],
    ['https://[2001:db8::1]', 443],
    ['http://localhost:8443', 8443],
    ['http://127.0.0.1', 80],
    ['http://[::1]:9', 9],
  ] as const) {
    const server = parseServer(url);
    assert.deepEqual([server.url, server.port], [url, port]);
  }
  writeFileSync(path.join(bad, 'missing.json'), JSON.stringify({ url: SERVER_URL, principal: 'dev' }));
  assert.match((await rejection(Salsa.connect({ agentFile: path.join(bad, 'missing.json') }), SalsaError)).detail, /missing field "key_file"/);
  writeFileSync(path.join(bad, 'not.json'), '{');
  assert.match((await rejection(Salsa.connect({ agentFile: path.join(bad, 'not.json') }), SalsaError)).detail, /it isn't JSON/);
  mkdirSync(path.join(tmp, 'rel', 'keys'), { recursive: true });
  writeKey(path.join(tmp, 'rel', 'keys', 'k.pem'));
  writeFileSync(path.join(tmp, 'rel', 'a.json'), JSON.stringify({ url: SERVER_URL, principal: 'p', key_file: 'keys/k.pem' }));
  const cwd = process.cwd();
  process.chdir(tmp);
  try {
    assert.equal((await Salsa.connect({ agentFile: 'rel/a.json' })).url, SERVER_URL);
  } finally {
    process.chdir(cwd);
  }

  // A bad key: another curve, a loose mode, not PKCS#8.
  for (const [name, curve, mode, want] of [
    ['p384.pem', 'P-384', 0o600, "isn't a P-256 private key"],
    ['loose.pem', 'P-256', 0o644, 'readable or writable by others (mode 644)'],
  ] as const) {
    writeKey(path.join(bad, name), curve, mode);
    writeFileSync(path.join(bad, 'k.json'), JSON.stringify({ url: SERVER_URL, principal: 'p', key_file: name }));
    const e = await rejection(Salsa.connect({ agentFile: path.join(bad, 'k.json') }), SalsaError);
    assert.ok(e.detail.includes(want) && e.detail.includes(path.join(bad, name)), e.detail);
  }
  writeFileSync(path.join(bad, 'text.pem'), 'not a key');
  chmodSync(path.join(bad, 'text.pem'), 0o600);
  writeFileSync(path.join(bad, 'k.json'), JSON.stringify({ url: SERVER_URL, principal: 'p', key_file: 'text.pem' }));
  assert.match((await rejection(Salsa.connect({ agentFile: path.join(bad, 'k.json') }), SalsaError)).detail, /isn't a PKCS#8 PEM file/);
  // --dev's file, missing: the message says what to do.
  process.env.SALSA_STATE_DIR = path.join(tmp, 'nothing');
  assert.match((await rejection(Salsa.connect(), SalsaError)).detail, /is salsa serve --dev running/);
});

test('DPoP proofs follow RFC 9449', async () => {
  const fake = new FakeSalsa();
  const file = writeAgent(scratch());
  const salsa = await fake.salsa(file);
  fake.rest = () => Response.json({ sessions: [] });
  await salsa.api.sessionList();
  await salsa.api.targetList({ q: 'dev', limit: 5 });
  const [token, first, second] = fake.requests;
  assert.equal(fake.tokens, 1);

  // The token request: the client credentials grant, a client assertion, a proof without ath.
  assert.equal(token!.url, `${SERVER_URL}/oauth/token`);
  assert.equal(token!.method, 'POST');
  const form = new URLSearchParams(token!.body);
  assert.equal(form.get('grant_type'), 'client_credentials');
  assert.equal(form.get('client_assertion_type'), 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer');
  const assertion = jwt(form.get('client_assertion')!);
  assert.deepEqual(assertion.header, { alg: 'ES256', typ: 'JWT' });
  const a = assertion.claims;
  assert.equal(a.iss, 'dev');
  assert.equal(a.sub, 'dev');
  assert.equal(a.aud, `${SERVER_URL}/oauth/token`);
  assert.equal((a.exp as number) - (a.iat as number), 60);
  assert.ok(Math.abs((a.iat as number) - Date.now() / 1000) < 5);
  const tokenProof = jwt(token!.headers.get('dpop')!);
  assert.equal(tokenProof.claims.htm, 'POST');
  assert.equal(tokenProof.claims.htu, `${SERVER_URL}/oauth/token`);
  assert.ok(!('ath' in tokenProof.claims));

  // Each request: the token, and a fresh proof bound to it, whose htu has no query.
  const jwk = tokenProof.header.jwk as JsonWebKey;
  assert.deepEqual(Object.keys(jwk).sort(), ['crv', 'kty', 'x', 'y']);
  assert.ok(await verifies(form.get('client_assertion')!, jwk));
  const jtis = new Set<unknown>();
  for (const [sent, htu] of [
    [first!, `${SERVER_URL}/api/v1/sessions`],
    [second!, `${SERVER_URL}/api/v1/targets`],
  ] as const) {
    assert.equal(sent.headers.get('authorization'), 'DPoP tok-1');
    const proof = jwt(sent.headers.get('dpop')!);
    assert.deepEqual(proof.header, { typ: 'dpop+jwt', alg: 'ES256', jwk });
    assert.equal(proof.claims.htm, 'GET');
    assert.equal(proof.claims.htu, htu);
    assert.equal(proof.claims.ath, createHash('sha256').update('tok-1').digest('base64url'));
    assert.equal(String(proof.claims.jti).length, 22);
    assert.equal(proof.signature.length, 64);
    assert.ok(await verifies(sent.headers.get('dpop')!, jwk), 'the proof verifies with its jwk');
    jtis.add(proof.claims.jti);
  }
  assert.ok(second!.url.endsWith('/api/v1/targets?q=dev&limit=5'), second!.url);
  jtis.add(tokenProof.claims.jti);
  assert.equal(jtis.size, 3);
});

test('tokens are reused and renewed', async () => {
  const fake = new FakeSalsa();
  const dir = scratch();
  const file = writeAgent(dir);
  const salsa = await fake.salsa(file);
  fake.rest = () => Response.json({ sessions: [] });
  // Calls at once share one token request.
  await Promise.all([salsa.api.sessionList(), salsa.api.sessionList(), salsa.mcp.listTools()]);
  assert.equal(fake.tokens, 1);
  await salsa.api.sessionList();
  assert.equal(fake.tokens, 1);

  // A 401 with invalid_token: a new token, and the request once more with a new proof.
  fake.unauthorized.push('DPoP error="invalid_token"');
  await salsa.api.sessionList();
  assert.equal(fake.tokens, 2);
  const [refused, renewed] = fake.requests.slice(-3).filter((r) => !r.url.endsWith('/oauth/token'));
  assert.equal(refused!.headers.get('authorization'), 'DPoP tok-1');
  assert.equal(renewed!.headers.get('authorization'), 'DPoP tok-2');
  assert.notEqual(refused!.headers.get('dpop'), renewed!.headers.get('dpop'));
  // Twice: the second 401 is the answer (a SalsaError, over REST as over MCP).
  fake.unauthorized.push('DPoP error="invalid_token"', 'DPoP error="invalid_token"');
  const e = await rejection(salsa.api.sessionList(), SalsaError);
  assert.equal(e.status, 401);
  assert.equal(e.code, 'unauthenticated');
  fake.unauthorized.push('DPoP error="invalid_dpop_proof"');
  const m = await rejection(salsa.mcp.listTools(), SalsaError);
  assert.equal(m.status, 401);
  assert.equal(m.code, 'unauthenticated');
  assert.equal(m.data?.www_authenticate, 'DPoP error="invalid_dpop_proof"');

  // A token is renewed within a minute of its end, and the key read again: a restarted --dev
  // server writes a new one.
  fake.expiresIn = 30;
  fake.unauthorized.push('DPoP error="invalid_token"');
  await salsa.api.sessionList();
  const before = fake.tokens;
  await salsa.api.sessionList();
  writeKey(path.join(dir, 'key.pem'));
  await salsa.api.sessionList();
  assert.equal(fake.tokens, before + 2);
  const proofs = fake.requests.filter((r) => r.url.endsWith('/oauth/token')).slice(-2);
  const jwks = proofs.map((r) => JSON.stringify(jwt(r.headers.get('dpop')!).header.jwk));
  assert.notEqual(jwks[0], jwks[1]);

  // The file read again names another server: the calls stay on the one they began with.
  writeAgent(dir, { url: 'https://127.0.0.1:9443' });
  fake.unauthorized.push('DPoP error="invalid_token"');
  await salsa.api.sessionList();
  await salsa.mcp.listTools();
  assert.ok(fake.requests.slice(-4).every((r) => r.url.startsWith(`${SERVER_URL}/`)));
});

test('errors carry code, retryable and retry-after', async () => {
  const fake = new FakeSalsa();
  const salsa = await fake.salsa(writeAgent(scratch()));
  // An MCP tool error: its structuredContent's members, and its image.
  fake.tools.shell_run = () => {
    throw new ToolError({ code: 'busy', message: 'the session is busy', retryable: true, retry_after: 2 }, picture(3));
  };
  const busy = await rejection(salsa.mcp.call('shell_run', { handle: HANDLE, cmd: 'true' }), SalsaError);
  assert.equal(busy.code, 'busy');
  assert.equal(busy.detail, 'the session is busy');
  assert.equal(busy.message, 'busy: the session is busy');
  assert.equal(busy.retryable, true);
  assert.equal(busy.retryAfter, 2);
  assert.deepEqual(busy.data, { code: 'busy', message: 'the session is busy', retryable: true, retry_after: 2 });
  assert.deepEqual(busy.image, { data: picture(3), mimeType: 'image/png' });
  // A JSON-RPC error.
  const rpc = await rejection(salsa.mcp.call('nothing', {}), SalsaError);
  assert.equal(rpc.code, 'protocol');
  assert.match(rpc.detail, /^-32602: no tool nothing/);
  // REST's envelope and problem details, as Python's rest_error reads them.
  fake.rest = () => Response.json({ error: { code: 'busy', message: 'later', retryable: true } }, { status: 409, headers: { 'Retry-After': '3' } });
  const rest = await rejection(salsa.api.sessionList(), SalsaError);
  assert.deepEqual([rest.status, rest.code, rest.detail, rest.retryable, rest.retryAfter], [409, 'busy', 'later', true, 3]);
  fake.rest = () =>
    new Response(JSON.stringify({ type: 'about:blank', title: 'Not Found', status: 404, code: 'not_found', detail: 'no such target', retryable: false }), {
      status: 404,
      headers: { 'Content-Type': 'application/problem+json' },
    });
  const problem = await rejection(salsa.api.targetGet('nope'), SalsaError);
  assert.deepEqual([problem.status, problem.code, problem.detail], [404, 'not_found', 'no such target']);
  // The token endpoint's refusal: its error and description.
  const other = new FakeSalsa();
  other.tokenAnswer = () => Response.json({ error: 'invalid_client', error_description: 'no such principal' }, { status: 401 });
  const refused = await rejection((await other.salsa(writeAgent(scratch()))).mcp.listTools(), SalsaError);
  assert.deepEqual([refused.code, refused.detail, refused.status], ['invalid_client', 'no such principal', 401]);
  // The network: unreachable, retryable.
  const down = await Salsa.connect({
    agentFile: writeAgent(scratch()),
    fetch: (() => Promise.reject(new TypeError('connect ECONNREFUSED 127.0.0.1:8443'))) as typeof fetch,
  });
  const gone = await rejection(down.api.sessionList(), SalsaError);
  assert.equal(gone.code, 'unreachable');
  assert.equal(gone.retryable, true);
  assert.match(gone.detail, /can't reach salsa serve at https:\/\/127\.0\.0\.1:8443: TypeError: connect ECONNREFUSED/);
  // An answer too slow: unreachable too, and said so.
  const slow = await Salsa.connect({
    agentFile: writeAgent(scratch()),
    timeoutMs: 50,
    fetch: ((_: unknown, init?: RequestInit) =>
      new Promise((_resolve, reject) => init?.signal?.addEventListener('abort', () => reject(init.signal!.reason)))) as typeof fetch,
  });
  const late = await rejection(slow.mcp.listTools(), SalsaError);
  assert.equal(late.code, 'unreachable');
  assert.match(late.detail, /didn't answer in time/);
});

test('the key, tokens and proofs never show in an inspection or an error', async () => {
  const fake = new FakeSalsa();
  const dir = scratch();
  const salsa = await fake.salsa(writeAgent(dir));
  fake.rest = () => Response.json({ error: { code: 'forbidden', message: 'no', retryable: false } }, { status: 403 });
  const e = await rejection(salsa.api.sessionList(), SalsaError);
  const pem = readFileSync(path.join(dir, 'key.pem'), 'utf8');
  const secrets = ['tok-1', ...fake.requests.flatMap((r) => [r.headers.get('dpop') ?? '', new URLSearchParams(r.body).get('client_assertion') ?? '']).filter(Boolean)];
  const shown = [inspect(salsa, { depth: 10, showHidden: true }), inspect(salsa.mcp, { depth: 10 }), inspect(e), JSON.stringify(e), String(e.stack)];
  for (const text of shown) {
    for (const secret of secrets) assert.ok(!text.includes(secret), `${text} holds a secret`);
    assert.ok(!text.includes(pem.split('\n')[1]!), `${text} holds the key`);
  }
  assert.match(inspect(salsa), /^Salsa\(url="https:\/\/127\.0\.0\.1:8443", principal="dev"\)$/);
  // A token and a proof go only to the agent file's server: another origin, or another port of
  // its host, is refused before anything is sent.
  const transport = new Transport(await loadAgentFile(path.join(dir, 'agent.json')), { dev: false, timeoutMs: 5_000, fetch: fake.fetch });
  const sent = fake.requests.length;
  for (const elsewhere of ['https://evil.test/api/v1/sessions', `${SERVER_URL}0/api/v1/sessions`, `${SERVER_URL}.evil.test/mcp`, SERVER_URL]) {
    const off = await rejection(transport.request(elsewhere), SalsaError);
    assert.equal(off.code, 'invalid_request', elsewhere);
  }
  assert.equal(fake.requests.length, sent);
  // A malformed token never reaches an error or a header.
  const odd = new FakeSalsa();
  odd.tokenAnswer = () => Response.json({ access_token: 'bad token\nX-Injected: 1', token_type: 'DPoP', expires_in: 600 });
  const bad = await rejection((await odd.salsa(writeAgent(scratch()))).mcp.listTools(), SalsaError);
  assert.equal(bad.code, 'unauthenticated');
  assert.ok(!bad.message.includes('bad token') && !inspect(bad).includes('bad token'));
  assert.equal(odd.requests.length, 1);
});

test('REST reports resumed', async () => {
  const fake = new FakeSalsa();
  const salsa = await fake.salsa(writeAgent(scratch()));
  const answers = [
    Response.json({ job: 1 }, { status: 201, headers: { 'Salsa-Resumed': 'true' } }),
    Response.json({ job: 2 }, { status: 201 }),
    Response.json({ error: { code: 'not_found', message: 'no', retryable: false } }, { status: 404, headers: { 'Salsa-Resumed': 'true' } }),
  ];
  fake.rest = () => answers.shift()!;
  assert.equal(salsa.lastResumed, false);
  await salsa.api.shellRun(HANDLE, { cmd: 'true' });
  assert.equal(salsa.lastResumed, true);
  await salsa.api.shellRun(HANDLE, { cmd: 'true' });
  assert.equal(salsa.lastResumed, false);
  await rejection(salsa.api.shellRun(HANDLE, { cmd: 'true' }), SalsaError);
  assert.equal(salsa.lastResumed, false);
  // MCP's results say it themselves.
  fake.tools.shell_run = () => ({ resumed: true, status: 'exited' });
  assert.equal((await salsa.mcp.call('shell_run', { handle: HANDLE, cmd: 'true' })).resumed, true);
});

test('an fs_read asks for the whole file unless told how much', async () => {
  const fake = new FakeSalsa();
  const salsa = await fake.salsa(writeAgent(scratch()));
  const asked: unknown[] = [];
  fake.tools.fs_read = (args) => {
    asked.push(args.limit);
    return { content: 'x', truncated: false };
  };
  await salsa.mcp.call('fs_read', { handle: HANDLE, path: '/x' });
  await salsa.mcp.call('fs_read', { handle: HANDLE, path: '/x', limit: 7 });
  // As Salsa sent it: a model's own call, with a model's default.
  await salsa.mcp.callRaw('fs_read', { handle: HANDLE, path: '/x' });
  assert.deepEqual(asked, [1_048_576, 7, undefined]);
});

test('MCP requests carry the protocol headers and meta', async () => {
  const fake = new FakeSalsa();
  const salsa = await fake.salsa(writeAgent(scratch()));
  fake.tools.shell_run = (args) => [{ status: 'exited', exit_code: 0, echo: args.cmd }, picture(2)];
  const result = await salsa.mcp.call('shell_run', { handle: HANDLE, cmd: 'echo hi' });
  assert.deepEqual(result.structured, { status: 'exited', exit_code: 0, echo: 'echo hi' });
  assert.equal(result.text, 'ok');
  assert.deepEqual(result.image, { data: picture(2), mimeType: 'image/png' });
  assert.equal(result.resumed, false);
  const tools = await salsa.mcp.listTools();
  assert.deepEqual(
    tools.map((t) => t.name),
    ['shell_run'],
  );
  await salsa.mcp.discover();
  const sent = fake.requests.filter((r) => r.url === `${SERVER_URL}/mcp`);
  assert.equal(sent.length, 3);
  const [call, listed, discovered] = sent;
  for (const r of sent) {
    assert.equal(r.method, 'POST');
    assert.equal(r.headers.get('mcp-protocol-version'), PROTOCOL_VERSION);
    assert.equal(r.headers.get('accept'), 'application/json, text/event-stream');
    assert.equal(r.headers.get('content-type'), 'application/json');
    const body = JSON.parse(r.body) as { jsonrpc: string; params: { _meta: Record<string, unknown> } };
    assert.equal(body.jsonrpc, '2.0');
    assert.deepEqual(body.params._meta, {
      'io.modelcontextprotocol/protocolVersion': PROTOCOL_VERSION,
      'io.modelcontextprotocol/clientCapabilities': {},
      'io.modelcontextprotocol/clientInfo': { name: CLIENT_NAME, version: VERSION },
      'salsa/structuredContent': true,
    });
  }
  assert.equal(call!.headers.get('mcp-method'), 'tools/call');
  assert.equal(call!.headers.get('mcp-name'), 'shell_run');
  assert.equal(call!.headers.get('mcp-param-handle'), HANDLE);
  assert.equal(listed!.headers.get('mcp-method'), 'tools/list');
  assert.equal(listed!.headers.get('mcp-name'), null);
  assert.equal(discovered!.headers.get('mcp-method'), 'server/discover');
  const ids = sent.map((r) => (JSON.parse(r.body) as { id: number }).id);
  assert.equal(new Set(ids).size, 3);
  // The SDK's version is its package's.
  const manifest = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { version: string };
  assert.equal(VERSION, manifest.version);
});
