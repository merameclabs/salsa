// Runs @salsa/sdk as its tarball installs it (checks/sdk/package.sh), on Node, against a stand-in
// for Salsa: a `fetch` that answers the token endpoint, REST and MCP, and checks each request's
// DPoP proof as Salsa's edge does (signed by the agent file's key, for this method and URL, bound
// to the token). The agent file is found through $SALSA_AGENT_FILE, as an agent's code finds it.
// Exits 1, saying what was wrong, when anything is.
//
//   node run.mjs          (in the project that installed the tarballs)

import { createHash, createPublicKey, generateKeyPairSync, verify } from 'node:crypto';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { ApiError, CLIENT_NAME, Salsa, SalsaError, VERSION } from '@salsa/sdk';

const URL_ = 'https://salsa.example.test:8443';
const TOKEN = 'token-of-the-agent';
const wrong = [];
const dir = mkdtempSync(path.join(tmpdir(), 'salsa-sdk-package-'));
process.on('exit', () => rmSync(dir, { recursive: true, force: true }));
const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
writeFileSync(path.join(dir, 'key.pem'), privateKey.export({ format: 'pem', type: 'pkcs8' }));
chmodSync(path.join(dir, 'key.pem'), 0o600);
writeFileSync(path.join(dir, 'agent.json'), JSON.stringify({ url: URL_, principal: 'ci', key_file: 'key.pem' }));
process.env.SALSA_AGENT_FILE = path.join(dir, 'agent.json');
const jwk = publicKey.export({ format: 'jwk' });

/** Checks one proof as the edge does: its jwk the agent's, its signature, htm, htu and ath. */
function checkProof(method, url, proof, token) {
  const [h, c, s] = (proof ?? '').split('.');
  if (s === undefined) return void wrong.push(`${method} ${url}: no DPoP proof`);
  const header = JSON.parse(Buffer.from(h, 'base64url').toString());
  const claims = JSON.parse(Buffer.from(c, 'base64url').toString());
  if (header.jwk?.x !== jwk.x || header.jwk?.y !== jwk.y || 'd' in header.jwk) wrong.push(`${url}: the proof's jwk isn't the agent's public key`);
  const key = createPublicKey({ key: header.jwk, format: 'jwk' });
  if (!verify('sha256', Buffer.from(`${h}.${c}`), { key, dsaEncoding: 'ieee-p1363' }, Buffer.from(s, 'base64url'))) {
    wrong.push(`${url}: the proof's signature doesn't verify`);
  }
  if (header.typ !== 'dpop+jwt' || header.alg !== 'ES256') wrong.push(`${url}: the proof's header is ${JSON.stringify(header)}`);
  const htu = url.split('?')[0];
  if (claims.htm !== method || claims.htu !== htu) wrong.push(`${url}: the proof is for ${claims.htm} ${claims.htu}`);
  const ath = token === null ? undefined : createHash('sha256').update(token).digest('base64url');
  if (claims.ath !== ath) wrong.push(`${url}: the proof's ath is ${claims.ath}, not ${ath}`);
}

const seen = [];
const send = async (input, init = {}) => {
  const url = String(input);
  const headers = new Headers(init.headers);
  const method = init.method ?? 'GET';
  seen.push(`${method} ${url.slice(URL_.length)}`);
  if (url === `${URL_}/oauth/token`) {
    checkProof(method, url, headers.get('DPoP'), null);
    const form = new URLSearchParams(String(init.body));
    if (form.get('grant_type') !== 'client_credentials') wrong.push(`the token request's grant is ${form.get('grant_type')}`);
    return Response.json({ access_token: TOKEN, token_type: 'DPoP', expires_in: 600 });
  }
  if (headers.get('Authorization') !== `DPoP ${TOKEN}`) wrong.push(`${url}: Authorization is ${headers.get('Authorization')}`);
  checkProof(method, url, headers.get('DPoP'), TOKEN);
  if (url === `${URL_}/api/v1/sessions`) return Response.json({ sessions: [{ handle: 'sh-1', target: 'dev-ssh' }] });
  if (url === `${URL_}/api/v1/sessions/nope/jobs`) return Response.json({ error: { code: 'not_found', message: 'no session', retryable: false } }, { status: 404 });
  if (url === `${URL_}/mcp`) {
    const msg = JSON.parse(String(init.body));
    const info = msg.params?._meta?.['io.modelcontextprotocol/clientInfo'];
    if (info?.name !== CLIENT_NAME || info?.version !== VERSION) wrong.push(`MCP's clientInfo is ${JSON.stringify(info)}`);
    if (headers.get('Mcp-Method') !== msg.method) wrong.push(`Mcp-Method is ${headers.get('Mcp-Method')}, for ${msg.method}`);
    if (msg.method === 'tools/list') return Response.json({ jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'shell_run' }] } });
    const sc = { code: 'busy', message: 'later', retryable: true, retry_after: 2 };
    return Response.json({ jsonrpc: '2.0', id: msg.id, result: { content: [{ type: 'text', text: 'busy' }], structuredContent: sc, isError: true } });
  }
  return new Response('no', { status: 500 });
};

const salsa = await Salsa.connect({ fetch: send });
if (salsa.url !== URL_) wrong.push(`connect() found ${salsa.url}, not $SALSA_AGENT_FILE's ${URL_}`);
const list = await salsa.api.sessionList();
if (list.sessions[0]?.handle !== 'sh-1') wrong.push(`sessionList answered ${JSON.stringify(list)}`);
const tools = await salsa.mcp.listTools();
if (tools.map((t) => t.name).join() !== 'shell_run') wrong.push(`listTools answered ${JSON.stringify(tools)}`);
try {
  await salsa.api.shellRun('nope', { cmd: 'true' });
  wrong.push('a 404 resolved');
} catch (e) {
  if (!(e instanceof ApiError) || e.code !== 'not_found') wrong.push(`a REST refusal is ${e}, not an ApiError not_found`);
}
try {
  await salsa.mcp.call('shell_run', { handle: 'sh-1', cmd: 'true' });
  wrong.push('a tool error resolved');
} catch (e) {
  if (!(e instanceof SalsaError) || e.code !== 'busy' || e.retryAfter !== 2) wrong.push(`a tool error is ${e}, not a SalsaError busy`);
}
salsa.close();
const want = ['POST /oauth/token', 'GET /api/v1/sessions', 'POST /mcp', 'POST /api/v1/sessions/nope/jobs', 'POST /mcp'];
if (seen.join() !== want.join()) wrong.push(`the requests were ${JSON.stringify(seen)}, not ${JSON.stringify(want)}`);
for (const line of wrong) console.error(`FAIL: ${line}`);
if (wrong.length > 0) process.exit(1);
console.log(`ok: @salsa/sdk ${VERSION} from its tarball signs in by $SALSA_AGENT_FILE, and calls REST and MCP with DPoP`);
